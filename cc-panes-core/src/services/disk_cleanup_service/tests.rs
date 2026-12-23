use super::*;
use std::process::Command;

const TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.\n";

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        Self { _dir: dir, root }
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }

    fn cargo_target(&self, path: &str) {
        self.write(&format!("{path}/CACHEDIR.TAG"), TAG);
        self.write(&format!("{path}/.rustc_info.json"), "{}");
        self.write(&format!("{path}/debug/.cargo-lock"), "");
        self.write(&format!("{path}/debug/deps/app"), &"x".repeat(9000));
    }

    fn git(&self, dir: &str, args: &[&str]) {
        let output = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(self.root.join(dir))
            .output()
            .expect("git");
        assert!(output.status.success(), "{output:?}");
    }

    fn path(&self, path: &str) -> String {
        text(&self.root.join(path))
    }

    fn scan(&self, service: &DiskCleanupService, project: &str) -> DiskCleanupReport {
        let root = DiskScanRoot {
            path: self.path(project),
            registered: true,
        };
        service.scan(&[root], &HashMap::new())
    }
}

fn paths(report: &DiskCleanupReport) -> Vec<String> {
    let mut paths = report
        .projects
        .iter()
        .flat_map(|project| project.artifacts.iter().map(|item| item.path.clone()))
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

#[test]
fn finds_every_kind_in_a_mixed_and_nested_project() {
    let sandbox = Sandbox::new();
    sandbox.write("code/app/Cargo.toml", "");
    sandbox.write("code/app/package.json", "{}");
    sandbox.write("code/app/target/debug/app", "x");
    sandbox.write("code/app/node_modules/a/package.json", "{}");
    sandbox.write("code/app/node_modules/a/node_modules/b/index.js", "");
    sandbox.write("code/app/packages/web/package.json", "{}");
    sandbox.write("code/app/packages/web/node_modules/c/index.js", "");
    sandbox.write("code/app/scripts/.venv/pyvenv.cfg", "");
    // 只有名字像、旁边没有对应项目文件的目录不算
    sandbox.write("code/app/docs/build/guide.html", "");
    sandbox.write("code/app/docs/target/notes.txt", "");

    let report = sandbox.scan(&DiskCleanupService::new(), "code/app");
    assert_eq!(
        paths(&report),
        [
            "code/app/node_modules",
            "code/app/packages/web/node_modules",
            "code/app/scripts/.venv",
            "code/app/target",
        ]
        .map(|path| sandbox.path(path))
    );
    assert_eq!(report.projects.len(), 1);
}

/// kondo-lib 0.9 的规则表：(项目文件, 它会清的目录)。
const KONDO: &[(&str, &[&str])] = &[
    ("Cargo.toml", &["target", ".xwin-cache"]),
    ("package.json", &["node_modules", ".angular", ".turbo"]),
    (
        "package.json",
        &["ios/build", "ios/DerivedData", ".expo", ".metro"],
    ),
    (
        "Assembly-CSharp.csproj",
        &["Library", "Temp", "Obj", "Logs", "MemoryCaptures"],
    ),
    ("stack.yaml", &[".stack-work"]),
    ("cabal.project", &["dist-newstyle"]),
    ("build.sbt", &["target", "project/target"]),
    ("pom.xml", &["target"]),
    ("build.gradle", &["build", ".gradle"]),
    ("build.gradle.kts", &["build", ".gradle"]),
    (
        "CMakeLists.txt",
        &["cmake-build-debug", "cmake-build-release"],
    ),
    ("Game.uproject", &["DerivedDataCache", "Intermediate"]),
    (
        "main.py",
        &[
            ".mypy_cache",
            ".pytest_cache",
            ".ruff_cache",
            "__pycache__",
            "__pypackages__",
        ],
    ),
    ("noxfile.py", &[".nox"]),
    ("tox.ini", &[".tox"]),
    ("pixi.toml", &[".pixi"]),
    ("composer.json", &["vendor"]),
    (
        "pubspec.yaml",
        &[
            "build",
            ".dart_tool",
            "linux/flutter/ephemeral",
            "windows/flutter/ephemeral",
        ],
    ),
    (
        "mix.exs",
        &["_build", ".elixir-tools", ".elixir_ls", ".lexical"],
    ),
    ("Package.swift", &[".build", ".swiftpm"]),
    ("build.zig", &["zig-cache", ".zig-cache", "zig-out"]),
    ("project.godot", &[".godot"]),
    ("App.csproj", &["bin", "obj"]),
    ("App.fsproj", &["bin", "obj"]),
    (".terraform.lock.hcl", &[".terraform"]),
    ("Podfile", &["Pods"]),
];

fn scan_one(marker: &str, dir: &str) -> (Vec<String>, String) {
    let sandbox = Sandbox::new();
    sandbox.write(&format!("code/app/{marker}"), "");
    sandbox.write(&format!("code/app/{dir}/file"), "");
    let report = sandbox.scan(&DiskCleanupService::new(), "code/app");
    (paths(&report), sandbox.path(&format!("code/app/{dir}")))
}

#[test]
fn covers_the_kondo_rules() {
    for (marker, dirs) in KONDO {
        for dir in *dirs {
            let (found, expected) = scan_one(marker, dir);
            assert_eq!(found, [expected], "{marker} -> {dir}");
        }
    }
}

#[test]
fn folders_that_may_hold_finished_work_are_left_out() {
    for (marker, dir) in [
        ("Assembly-CSharp.csproj", "Build"),
        ("Assembly-CSharp.csproj", "Builds"),
        ("Game.uproject", "Saved"),
        ("Game.uproject", "Binaries"),
        ("Game.uproject", "Build"),
        ("notes.ipynb", ".ipynb_checkpoints"),
        // 没有编译过的痕迹就不当成 CMake 产物
        ("CMakeLists.txt", "build"),
        // 只有 ios/build 算，别的子目录里的 build 不算
        ("package.json", "docs/build"),
    ] {
        assert!(scan_one(marker, dir).0.is_empty(), "{marker} -> {dir}");
    }
}

#[test]
fn a_directory_tracked_by_git_is_never_offered() {
    let sandbox = Sandbox::new();
    sandbox.write("code/app/composer.json", "{}");
    sandbox.write("code/app/vendor/lib.php", "");
    fs::create_dir_all(sandbox.root.join("code/app")).expect("mkdir");
    sandbox.git("code/app", &["init", "-q"]);
    let service = DiskCleanupService::new();
    assert_eq!(paths(&sandbox.scan(&service, "code/app")).len(), 1);

    // 扫描之后才提交进仓库：清理前的复核要拦住
    sandbox.git("code/app", &["add", "."]);
    assert_eq!(
        service.clean(&sandbox.path("code/app/vendor")),
        DiskCleanOutcome::NotCleanable
    );
    assert!(sandbox.root.join("code/app/vendor/lib.php").exists());
    assert!(paths(&sandbox.scan(&service, "code/app")).is_empty());
}

#[test]
fn worktrees_are_grouped_under_their_main_repository() {
    let sandbox = Sandbox::new();
    sandbox.write("code/app/package.json", "{}");
    sandbox.write("code/app/.gitignore", "node_modules\n");
    sandbox.git("code/app", &["init", "-q"]);
    sandbox.git("code/app", &["add", "."]);
    sandbox.git("code/app", &["commit", "-qm", "init"]);
    sandbox.git("code/app", &["worktree", "add", "-q", "../app-fix"]);
    sandbox.write("code/app-fix/node_modules/a.js", "");

    let report = sandbox.scan(&DiskCleanupService::new(), "code/app");
    assert_eq!(report.projects.len(), 1);
    assert_eq!(report.projects[0].path, sandbox.path("code/app"));
    let artifact = &report.projects[0].artifacts[0];
    assert_eq!(artifact.location, sandbox.path("code/app-fix"));
    assert!(artifact.project_active_ms.is_some());
}

#[test]
fn external_cargo_targets_are_found_and_unclaimed_ones_are_shared() {
    let sandbox = Sandbox::new();
    sandbox.write("code/app/Cargo.toml", "");
    sandbox.write(
        "code/app/.cargo/config.toml",
        "[build]\ntarget-dir = \"../app-target\"\n",
    );
    sandbox.cargo_target("code/app-target");
    sandbox.cargo_target("code/target-old");
    sandbox.write("code/target-notes/readme.txt", "");

    let report = sandbox.scan(&DiskCleanupService::new(), "code/app");
    let own = report.projects.iter().find(|p| !p.shared).expect("own");
    let shared = report.projects.iter().find(|p| p.shared).expect("shared");
    assert_eq!(own.path, sandbox.path("code/app"));
    assert_eq!(own.artifacts[0].path, sandbox.path("code/app-target"));
    assert_eq!(shared.path, sandbox.path("code"));
    assert_eq!(shared.artifacts.len(), 1);
    assert_eq!(shared.artifacts[0].path, sandbox.path("code/target-old"));
}

#[test]
fn cleaning_a_cargo_target_keeps_unrecognised_files() {
    let sandbox = Sandbox::new();
    sandbox.write("code/app/Cargo.toml", "");
    sandbox.cargo_target("code/target-a");
    sandbox.cargo_target("code/target-b");
    sandbox.write("code/target-a/app-backup/old.dmg", "keep me");
    let service = DiskCleanupService::new();
    sandbox.scan(&service, "code/app");

    let usage = service
        .measure(&sandbox.path("code/target-a"))
        .expect("measure");
    assert_eq!(usage.kept, ["app-backup"]);
    assert!(usage.size_bytes >= 9000);

    for target in ["code/target-a", "code/target-b"] {
        assert_eq!(
            service.clean(&sandbox.path(target)),
            DiskCleanOutcome::Cleaned
        );
    }
    assert!(sandbox
        .root
        .join("code/target-a/app-backup/old.dmg")
        .exists());
    assert!(!sandbox.root.join("code/target-a/debug").exists());
    assert!(!sandbox.root.join("code/target-b").exists());
}

#[test]
fn only_scanned_paths_can_be_measured_or_cleaned() {
    let sandbox = Sandbox::new();
    sandbox.write("code/app/package.json", "{}");
    sandbox.write("code/app/node_modules/a.js", "");
    let service = DiskCleanupService::new();
    let path = sandbox.path("code/app/node_modules");
    assert_eq!(service.clean(&path), DiskCleanOutcome::NotCleanable);
    assert!(service.measure(&path).is_err());
    sandbox.scan(&service, "code/app");
    assert_eq!(
        service.clean(&sandbox.path("code/app")),
        DiskCleanOutcome::NotCleanable
    );
    assert_eq!(service.clean(&path), DiskCleanOutcome::Cleaned);
    assert!(sandbox.root.join("code/app/package.json").exists());
}

#[cfg(unix)]
#[test]
fn a_symlinked_target_survives_as_an_empty_directory() {
    let sandbox = Sandbox::new();
    sandbox.write("code/app/Cargo.toml", "");
    sandbox.write(
        "code/app/.cargo/config.toml",
        "[build]\ntarget-dir = \"../app-target\"\n",
    );
    sandbox.cargo_target("disk2/app-target");
    std::os::unix::fs::symlink(
        sandbox.root.join("disk2/app-target"),
        sandbox.root.join("code/app-target"),
    )
    .expect("symlink");
    let service = DiskCleanupService::new();
    let report = sandbox.scan(&service, "code/app");
    let artifact = &report.projects[0].artifacts[0];
    assert_eq!(artifact.path, sandbox.path("disk2/app-target"));
    assert_eq!(artifact.linked_from, Some(sandbox.path("code/app-target")));

    assert_eq!(service.clean(&artifact.path), DiskCleanOutcome::Cleaned);
    assert!(sandbox.root.join("code/app-target").is_dir());
    assert!(!sandbox.root.join("disk2/app-target/debug").exists());
}

#[cfg(unix)]
#[test]
fn linked_node_modules_are_left_to_their_owner() {
    let sandbox = Sandbox::new();
    sandbox.write("code/app/package.json", "{}");
    sandbox.write("elsewhere/a.js", "");
    std::os::unix::fs::symlink(
        sandbox.root.join("elsewhere"),
        sandbox.root.join("code/app/node_modules"),
    )
    .expect("symlink");
    assert!(paths(&sandbox.scan(&DiskCleanupService::new(), "code/app")).is_empty());
}

#[cfg(unix)]
#[test]
fn hard_links_are_counted_once() {
    let sandbox = Sandbox::new();
    sandbox.write("one/a", &"x".repeat(100_000));
    let (single, _) = usage::measure(vec![sandbox.root.join("one")]);
    fs::hard_link(sandbox.root.join("one/a"), sandbox.root.join("one/b")).expect("link");
    let (linked, _) = usage::measure(vec![sandbox.root.join("one")]);
    assert_eq!(single, linked);
}

#[cfg(unix)]
#[test]
fn a_folder_used_by_a_running_process_is_refused() {
    let sandbox = Sandbox::new();
    sandbox.write("code/app/package.json", "{}");
    sandbox.write("code/app/node_modules/a.js", "");
    let service = DiskCleanupService::new();
    let mut child = Command::new("sleep")
        .arg("30")
        .current_dir(sandbox.root.join("code/app/node_modules"))
        .spawn()
        .expect("spawn");
    let report = sandbox.scan(&service, "code/app");
    let outcome = service.clean(&sandbox.path("code/app/node_modules"));
    child.kill().expect("kill");
    child.wait().expect("wait");
    assert_eq!(
        report.projects[0].artifacts[0].in_use_by.as_deref(),
        Some("sleep")
    );
    assert!(
        matches!(outcome, DiskCleanOutcome::InUse { .. }),
        "{outcome:?}"
    );
}

#[cfg(unix)]
#[test]
fn process_paths_are_resolved_before_comparing() {
    let sandbox = Sandbox::new();
    sandbox.write("disk2/target/debug/app", "");
    sandbox.write("code/app/Cargo.toml", "");
    std::os::unix::fs::symlink(
        sandbox.root.join("disk2/target"),
        sandbox.root.join("code/target"),
    )
    .expect("symlink");
    let app = sandbox.root.join("code/app");
    let target = sandbox.root.join("disk2/target");
    // cargo 启动程序的写法：`<worktree>/../target/debug/app`
    for written in ["../target/debug/app", "../target/debug/not-built-yet"] {
        assert!(usage::real_path(Some(&app), Path::new(written)).starts_with(&target));
    }
    assert!(usage::real_path(None, &app.join("../target/debug/app")).starts_with(&target));
    assert_eq!(
        usage::argument_path("dependency=../target/debug/deps"),
        Some(PathBuf::from("../target/debug/deps"))
    );
    assert_eq!(usage::argument_path("--release"), None);
}

#[test]
fn only_disks_holding_the_home_folder_or_projects_are_reported() {
    let sandbox = Sandbox::new();
    let service = DiskCleanupService::new();
    let all = service.volumes();
    let used = service.volumes_of(&[sandbox.path(""), sandbox.path("missing")]);
    assert!(used.len() <= 2 && used.len() <= all.len());
    let home = dunce::canonicalize(dirs::home_dir().expect("home")).expect("canonical");
    let expected = volume_of(&home, &all);
    assert_eq!(used.is_empty(), all.is_empty());
    assert!(expected.is_none() || used.iter().any(|v| Some(&v.mount) == expected.as_ref()));
}

/// 手动对着真实目录只读跑一遍：`DISK_SCAN_ROOT=/path cargo test ... -- --ignored --nocapture`
#[test]
#[ignore = "reads a real folder"]
fn report_real_folder() {
    let root = std::env::var("DISK_SCAN_ROOT").expect("DISK_SCAN_ROOT");
    let service = DiskCleanupService::new();
    let started = std::time::Instant::now();
    let report = service.scan(
        &[DiskScanRoot {
            path: root,
            registered: true,
        }],
        &HashMap::new(),
    );
    println!("scan {:?}", started.elapsed());
    for project in &report.projects {
        println!(
            "{} shared={} n={}",
            project.path,
            project.shared,
            project.artifacts.len()
        );
        for item in &project.artifacts {
            let started = std::time::Instant::now();
            let usage = service.measure(&item.path).expect("measure");
            println!(
                "  {:>8} MB {:>6?} {} {} vol={:?} use={:?} kept={:?}",
                usage.size_bytes >> 20,
                started.elapsed(),
                item.tool,
                item.path,
                item.volume,
                item.in_use_by,
                usage.kept
            );
        }
    }
}
