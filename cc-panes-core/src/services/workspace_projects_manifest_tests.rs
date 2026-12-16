use super::*;

fn project(path: &str) -> ManifestProject {
    ManifestProject {
        path: path.to_string(),
        alias: String::new(),
        branch: "main".to_string(),
        status: "clean".to_string(),
    }
}

fn paths(manifest: &ProjectsManifest, machine: &str) -> Vec<String> {
    manifest
        .machines
        .get(machine)
        .map(|s| s.projects.iter().map(|p| p.path.clone()).collect())
        .unwrap_or_default()
}

#[test]
fn alternating_writers_never_drop_each_other() {
    let mut manifest = ProjectsManifest::default();
    replace_machine(&mut manifest, "win", vec![project(r"D:\a")]);
    replace_machine(&mut manifest, "mac", vec![project("/Users/me/b")]);
    replace_machine(
        &mut manifest,
        "win",
        vec![project(r"D:\a"), project(r"D:\c")],
    );
    assert_eq!(paths(&manifest, "win"), vec![r"D:\a", r"D:\c"]);
    assert_eq!(paths(&manifest, "mac"), vec!["/Users/me/b"]);

    // 本机清空项目只去掉本机那一段
    replace_machine(&mut manifest, "mac", Vec::new());
    assert!(!manifest.machines.contains_key("mac"));
    assert_eq!(paths(&manifest, "win"), vec![r"D:\a", r"D:\c"]);
}

#[test]
fn render_then_parse_round_trips_awkward_paths() {
    let mut manifest = ProjectsManifest::default();
    let mut quoted = project(r"D:\repos\a,b: #1");
    quoted.alias = "say \"hi\"".to_string();
    replace_machine(&mut manifest, "win-pc", vec![quoted]);
    replace_machine(
        &mut manifest,
        "mac",
        vec![project(r"\\wsl.localhost\Ubuntu\home\me\x")],
    );
    let rendered = render(&manifest).unwrap();
    assert!(rendered.starts_with("# CC-Panes"));
    assert_eq!(
        serde_yaml::from_str::<ProjectsManifest>(&rendered).unwrap(),
        manifest
    );
}

#[test]
fn legacy_csv_is_imported_then_adopted_by_owner() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(LEGACY_CSV_FILE_NAME),
        "path,alias,branch,status\r\nD:\\repos\\team,,main,clean\r\n\"/Users/me/a,b\",x,dev,dirty\r\n",
    )
    .unwrap();

    let mut manifest = load(dir.path());
    assert_eq!(
        paths(&manifest, UNATTRIBUTED_MACHINE),
        vec![r"D:\repos\team", "/Users/me/a,b"]
    );

    replace_machine(&mut manifest, "mac", vec![project("/Users/me/a,b")]);
    save(dir.path(), &manifest).unwrap();

    assert!(!dir.path().join(LEGACY_CSV_FILE_NAME).exists());
    let reloaded = load(dir.path());
    assert_eq!(
        paths(&reloaded, UNATTRIBUTED_MACHINE),
        vec![r"D:\repos\team"]
    );
    assert_eq!(paths(&reloaded, "mac"), vec!["/Users/me/a,b"]);
}

#[test]
fn csv_written_later_by_old_version_is_merged_not_duplicated() {
    let dir = tempfile::tempdir().unwrap();
    let mut manifest = ProjectsManifest::default();
    replace_machine(&mut manifest, "mac", vec![project("/Users/me/b")]);
    save(dir.path(), &manifest).unwrap();
    // 另一台机器的旧版本又整份写了一次 csv
    fs::write(
        dir.path().join(LEGACY_CSV_FILE_NAME),
        "path,alias,branch,status\n/Users/me/b,,main,clean\nD:\\a,,main,clean\n",
    )
    .unwrap();

    let reloaded = load(dir.path());
    assert_eq!(paths(&reloaded, "mac"), vec!["/Users/me/b"]);
    assert_eq!(paths(&reloaded, UNATTRIBUTED_MACHINE), vec![r"D:\a"]);
}

#[test]
fn corrupt_yaml_or_headerless_csv_degrades_to_empty() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(MANIFEST_FILE_NAME), "machines: [oops").unwrap();
    fs::write(dir.path().join(LEGACY_CSV_FILE_NAME), "foo,bar\n1,2\n").unwrap();
    assert_eq!(load(dir.path()), ProjectsManifest::default());
    // 坏文件留底，不被随后的 save 覆盖掉
    assert_eq!(
        fs::read_to_string(dir.path().join(CORRUPT_BACKUP_FILE_NAME)).unwrap(),
        "machines: [oops"
    );
    assert!(!dir.path().join(MANIFEST_FILE_NAME).exists());
}

#[test]
fn machine_label_is_never_empty() {
    let label = current_machine_label();
    assert!(!label.is_empty());
    assert!(!label.ends_with(".local"));
}
