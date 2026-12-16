use super::*;
use tempfile::TempDir;

fn temp_dir() -> TempDir {
    tempfile::tempdir().expect("temp dir")
}

fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).expect("canonicalize")
}

fn key(path: &Path) -> String {
    config_key(&canonical(path))
}

fn write_config(path: &Path, value: Value) {
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn git_repo(root: &Path) {
    fs::create_dir_all(root.join(".git/worktrees/feature")).unwrap();
}

fn git_worktree(main: &Path, worktree: &Path) {
    fs::create_dir_all(worktree).unwrap();
    let git_dir = canonical(main).join(".git/worktrees/feature");
    fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", git_dir.display()),
    )
    .unwrap();
}

#[test]
fn keys_for_plain_directory_are_just_itself() {
    let dir = temp_dir();
    assert_eq!(trust_keys_for(dir.path()), vec![key(dir.path())]);
}

#[test]
fn keys_for_repo_subdirectory_include_repo_root() {
    let dir = temp_dir();
    git_repo(dir.path());
    let sub = dir.path().join("src/deep");
    fs::create_dir_all(&sub).unwrap();
    assert_eq!(trust_keys_for(&sub), vec![key(&sub), key(dir.path())]);
}

#[test]
fn keys_for_worktree_include_main_repo() {
    let dir = temp_dir();
    let main = dir.path().join("repo");
    let worktree = dir.path().join("repo-feature");
    git_repo(&main);
    git_worktree(&main, &worktree);
    assert_eq!(trust_keys_for(&worktree), vec![key(&worktree), key(&main)]);
}

#[test]
fn keys_for_missing_path_are_empty() {
    assert!(trust_keys_for(Path::new("/definitely/not/here")).is_empty());
}

#[test]
fn registration_covers_project_subdirectories_and_worktrees_only() {
    let dir = temp_dir();
    let main = dir.path().join("repo");
    let worktree = dir.path().join("repo-feature");
    let stranger = dir.path().join("repo-stranger");
    git_repo(&main);
    git_worktree(&main, &worktree);
    fs::create_dir_all(main.join("src")).unwrap();
    fs::create_dir_all(&stranger).unwrap();
    let registered = vec![main.clone()];

    assert!(is_registered(&main, &registered));
    assert!(is_registered(&main.join("src"), &registered));
    assert!(is_registered(&worktree, &registered));
    assert!(
        !is_registered(&stranger, &registered),
        "前缀相同的陌生目录不算"
    );
    assert!(!is_registered(dir.path(), &registered), "上级目录不算");
}

#[test]
fn config_files_cover_home_and_given_dirs_but_only_existing() {
    let dir = temp_dir();
    let home = dir.path();
    let account = home.join("accounts/1/config");
    let empty_account = home.join("accounts/2/config");
    let profile = home.join("profile");
    fs::create_dir_all(&account).unwrap();
    fs::create_dir_all(&empty_account).unwrap();
    fs::create_dir_all(&profile).unwrap();
    for file in [
        home.join(CONFIG_FILE_NAME),
        account.join(CONFIG_FILE_NAME),
        profile.join(CONFIG_FILE_NAME),
    ] {
        write_config(&file, json!({}));
    }

    assert_eq!(
        existing_config_files(
            home,
            &[
                profile.clone(),
                home.join("missing"),
                account.clone(),
                empty_account,
                profile.clone(),
            ]
        ),
        vec![
            home.join(CONFIG_FILE_NAME),
            profile.join(CONFIG_FILE_NAME),
            account.join(CONFIG_FILE_NAME),
        ]
    );
}

#[test]
fn only_registered_launch_directories_are_trusted_in_every_config() {
    let dir = temp_dir();
    let home = dir.path().join("home");
    let account = dir.path().join("account");
    let project = dir.path().join("project");
    let stranger = dir.path().join("stranger");
    for path in [&home, &account, &project, &stranger] {
        fs::create_dir_all(path).unwrap();
    }
    write_config(&home.join(CONFIG_FILE_NAME), json!({}));
    write_config(&account.join(CONFIG_FILE_NAME), json!({}));
    let registered = [project.clone()];
    let accounts = [account.clone()];

    trust_registered(
        &home,
        std::slice::from_ref(&stranger),
        &registered,
        &accounts,
    );
    assert_eq!(read_json(&home.join(CONFIG_FILE_NAME)), json!({}));

    trust_registered(
        &home,
        &[project.clone(), stranger.clone()],
        &registered,
        &accounts,
    );
    for config in [&home, &account] {
        let projects = read_json(&config.join(CONFIG_FILE_NAME))["projects"].clone();
        assert_eq!(projects[key(&project)]["hasTrustDialogAccepted"], true);
        assert!(projects.get(key(&stranger)).is_none());
    }
}

#[test]
fn marks_new_project_with_cli_defaults_and_keeps_everything_else() {
    let dir = temp_dir();
    let file = dir.path().join(CONFIG_FILE_NAME);
    write_config(
        &file,
        json!({
            "oauthAccount": {"id": "keep"},
            "projects": {"/other": {"hasTrustDialogAccepted": false, "allowedTools": ["x"]}},
        }),
    );

    let outcome = ensure_trusted(&file, &["/new".to_string()]).unwrap();

    assert_eq!(outcome, TrustWriteOutcome::Written);
    let config = read_json(&file);
    assert_eq!(config["oauthAccount"]["id"], "keep");
    assert_eq!(
        config["projects"]["/other"]["hasTrustDialogAccepted"],
        false
    );
    assert_eq!(config["projects"]["/other"]["allowedTools"][0], "x");
    assert_eq!(config["projects"]["/new"]["hasTrustDialogAccepted"], true);
    assert_eq!(config["projects"]["/new"]["mcpServers"], json!({}));
}

#[test]
fn existing_project_only_gets_the_flag_flipped() {
    let dir = temp_dir();
    let file = dir.path().join(CONFIG_FILE_NAME);
    write_config(
        &file,
        json!({"projects": {"/p": {"allowedTools": ["Bash"], "hasTrustDialogAccepted": false}}}),
    );

    ensure_trusted(&file, &["/p".to_string()]).unwrap();

    assert_eq!(
        read_json(&file)["projects"]["/p"],
        json!({"allowedTools": ["Bash"], "hasTrustDialogAccepted": true})
    );
}

#[test]
fn already_trusted_does_not_rewrite_or_need_the_lock() {
    let dir = temp_dir();
    let file = dir.path().join(CONFIG_FILE_NAME);
    let original = r#"{ "projects":   {"/p": {"hasTrustDialogAccepted": true}} }"#;
    fs::write(&file, original).unwrap();
    fs::create_dir(dir.path().join(".claude.json.lock")).unwrap();

    let outcome = ensure_trusted(&file, &["/p".to_string()]).unwrap();

    assert_eq!(outcome, TrustWriteOutcome::AlreadyTrusted);
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
}

#[test]
fn unparseable_config_is_left_untouched() {
    let dir = temp_dir();
    let file = dir.path().join(CONFIG_FILE_NAME);
    fs::write(&file, "{ not json").unwrap();

    assert!(ensure_trusted(&file, &["/p".to_string()]).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "{ not json");
}

#[test]
fn non_object_shapes_are_left_untouched() {
    let dir = temp_dir();
    let file = dir.path().join(CONFIG_FILE_NAME);
    let original = r#"{"projects":[]}"#;
    fs::write(&file, original).unwrap();

    assert!(ensure_trusted(&file, &["/p".to_string()]).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
}

#[test]
fn busy_lock_gives_up_without_writing() {
    let dir = temp_dir();
    let file = dir.path().join(CONFIG_FILE_NAME);
    fs::write(&file, "{}").unwrap();
    let lock = dir.path().join(".claude.json.lock");
    fs::create_dir(&lock).unwrap();

    let outcome = ensure_trusted(&file, &["/p".to_string()]).unwrap();

    assert_eq!(outcome, TrustWriteOutcome::LockBusy);
    assert_eq!(fs::read_to_string(&file).unwrap(), "{}");
    assert!(lock.is_dir(), "别人的锁不能被我们删掉");
}

#[test]
fn lock_is_released_after_writing() {
    let dir = temp_dir();
    let file = dir.path().join(CONFIG_FILE_NAME);
    fs::write(&file, "{}").unwrap();

    ensure_trusted(&file, &["/p".to_string()]).unwrap();

    assert!(!dir.path().join(".claude.json.lock").exists());
}

#[cfg(unix)]
#[test]
fn keeps_private_permissions_and_symlinks() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = temp_dir();
    let real = dir.path().join("real.json");
    fs::write(&real, "{}").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join(CONFIG_FILE_NAME);
    symlink(&real, &link).unwrap();

    ensure_trusted(&link, &["/p".to_string()]).unwrap();

    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        fs::metadata(&real).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        read_json(&real)["projects"]["/p"]["hasTrustDialogAccepted"],
        true
    );
}
