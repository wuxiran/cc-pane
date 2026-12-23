use super::*;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Guest {
    _temp: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
}

impl Guest {
    /// 目录名带空格、引号、`$` 和中文，顺带验证引用规则。
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = dunce::canonicalize(temp.path()).unwrap();
        let guest = Self {
            home: base.join("home"),
            root: base.join("my $re'po 项目"),
            _temp: temp,
        };
        fs::create_dir_all(guest.root.join("sub dir")).unwrap();
        fs::create_dir(&guest.home).unwrap();
        // 这些用户配置会改写 diff / apply 的行为，脚本必须不受影响。
        fs::write(
            guest.home.join(".gitconfig"),
            "[user]\nname=T\nemail=t@example.invalid\n[diff]\nnoprefix=true\n[color]\ndiff=always\nui=always\n[apply]\nwhitespace=fix\n",
        )
        .unwrap();
        fs::write(guest.home.join(".bash_profile"), "echo 'status=noise'\n").unwrap();
        guest.git(&["init", "-q"]);
        fs::write(guest.root.join("sub dir/file.txt"), "base\n").unwrap();
        fs::write(guest.root.join("gone.txt"), "gone\n").unwrap();
        fs::write(guest.root.join(".gitignore"), "ignored/\n").unwrap();
        guest.git(&["add", "."]);
        guest.git(&["commit", "-qm", "base"]);
        guest
    }

    fn git_at(&self, dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("HOME", &self.home)
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_at(&self.root, args)
    }

    fn plan(&self, cwd: &Path) -> ForkPlan {
        ForkPlan::new(cwd.to_str().unwrap().to_string())
    }

    fn run_with(&self, plan: &ForkPlan, args: &[&str]) -> Output {
        crate::utils::output_with_stdin(
            Command::new("bash")
                .args(args)
                .env("HOME", &self.home)
                .env_remove("XDG_CONFIG_HOME")
                .current_dir("/"),
            plan.script().into_bytes(),
            Duration::from_secs(60),
        )
        .unwrap()
    }

    fn fork(&self, plan: &ForkPlan) -> AppResult<String> {
        parse_result(&self.run_with(plan, &["-l", "-s"]), "Ubuntu", plan)
    }

    fn hook(&self, body: &str) {
        let hook = self.root.join(".git/hooks/post-checkout");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn container(&self) -> PathBuf {
        let name = self.root.file_name().unwrap().to_str().unwrap();
        self.root.with_file_name(format!("{name}-worktrees"))
    }

    /// 分叉会动到的全部状态：引用、worktree 登记、源目录改动、容器目录。
    fn state(&self) -> (String, String, String, bool) {
        (
            self.git(&["for-each-ref"]),
            self.git(&["worktree", "list", "--porcelain"]),
            self.git(&["-c", "color.ui=false", "status", "--porcelain"]),
            self.container().exists(),
        )
    }

    fn assert_fails_clean(&self, plan: &ForkPlan, code: &str) -> AppError {
        let before = self.state();
        let error = self.fork(plan).unwrap_err();
        assert_eq!(error.code(), Some(code), "{error}");
        assert_eq!(self.state(), before);
        error
    }
}

#[test]
fn fork_carries_uncommitted_work_and_leaves_the_source_alone() {
    let guest = Guest::new();
    let sub = guest.root.join("sub dir");
    fs::write(sub.join("file.txt"), "staged\n").unwrap();
    guest.git(&["add", "sub dir/file.txt"]);
    fs::write(sub.join("file.txt"), "working  \n").unwrap();
    fs::remove_file(guest.root.join("gone.txt")).unwrap();
    fs::write(guest.root.join("bin.dat"), [0u8, 159, 146, 150]).unwrap();
    fs::create_dir_all(sub.join("deep/新 er")).unwrap();
    fs::write(sub.join("deep/新 er/run.sh"), "echo\n").unwrap();
    fs::set_permissions(
        sub.join("deep/新 er/run.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::create_dir(guest.root.join("ignored")).unwrap();
    fs::write(guest.root.join("ignored/private"), "x").unwrap();
    let index = fs::read(guest.root.join(".git/index")).unwrap();
    let status = guest.state().2;

    let plan = guest.plan(&sub);
    let cwd = PathBuf::from(guest.fork(&plan).unwrap());

    let target = guest.container().join(&plan.name);
    assert_eq!(cwd, target.join("sub dir"));
    // 行尾空格要原样保留（用户配了 apply.whitespace=fix）。
    assert_eq!(
        fs::read_to_string(cwd.join("file.txt")).unwrap(),
        "working  \n"
    );
    assert!(!target.join("gone.txt").exists());
    assert_eq!(
        fs::read(target.join("bin.dat")).unwrap(),
        [0u8, 159, 146, 150]
    );
    let script = cwd.join("deep/新 er/run.sh");
    assert_eq!(fs::read_to_string(&script).unwrap(), "echo\n");
    assert_ne!(
        fs::metadata(&script).unwrap().permissions().mode() & 0o111,
        0
    );
    assert!(!target.join("ignored").exists());
    assert_eq!(
        guest.git_at(&target, &["branch", "--show-current"]).trim(),
        plan.branch
    );

    assert_eq!(fs::read(guest.root.join(".git/index")).unwrap(), index);
    assert_eq!(guest.state().2, status);
}

#[test]
fn clean_repository_root_and_a_second_fork_share_the_container() {
    let guest = Guest::new();
    for _ in 0..2 {
        let plan = guest.plan(&guest.root);
        let cwd = guest.fork(&plan).unwrap();
        assert_eq!(Path::new(&cwd), guest.container().join(&plan.name));
    }
    assert_eq!(fs::read_dir(guest.container()).unwrap().count(), 2);
}

#[test]
fn home_relative_source_is_expanded_in_the_guest() {
    let guest = Guest::new();
    symlink(&guest.root, guest.home.join("repo")).unwrap();
    let cwd = guest.fork(&ForkPlan::new("~/repo".into())).unwrap();
    assert!(Path::new(&cwd).starts_with(guest.container()));
}

#[test]
fn invalid_sources_fail_before_anything_is_created() {
    let guest = Guest::new();
    guest.assert_fails_clean(
        &guest.plan(&guest.root.join("missing")),
        EC::FORK_WSL_CWD_MISSING,
    );
    guest.assert_fails_clean(&guest.plan(&guest.home), EC::FORK_WSL_NOT_GIT_REPO);

    let empty = guest.home.join("empty");
    fs::create_dir(&empty).unwrap();
    guest.git_at(&empty, &["init", "-q"]);
    guest.assert_fails_clean(&guest.plan(&empty), EC::FORK_WSL_NO_COMMIT);
    assert!(!guest.home.join("empty-worktrees").exists());

    symlink("missing", guest.root.join("link")).unwrap();
    let error = guest.assert_fails_clean(&guest.plan(&guest.root), EC::FORK_WSL_UNSUPPORTED_FILE);
    assert_eq!(error.params().unwrap()["path"], "link");
}

#[test]
fn missing_git_is_reported() {
    let guest = Guest::new();
    let tools = guest.home.join("tools");
    fs::create_dir(&tools).unwrap();
    for tool in ["mktemp", "rm", "tail"] {
        symlink(which::which(tool).unwrap(), tools.join(tool)).unwrap();
    }
    fs::write(
        guest.home.join(".bash_profile"),
        format!("PATH='{}'\n", tools.display()),
    )
    .unwrap();
    guest.assert_fails_clean(&guest.plan(&guest.root), EC::FORK_WSL_GIT_MISSING);
}

#[test]
fn existing_branch_or_directory_is_never_reused_or_removed() {
    let guest = Guest::new();
    let plan = guest.plan(&guest.root);
    guest.git(&["branch", &plan.branch]);
    guest.assert_fails_clean(&plan, EC::FORK_WSL_BRANCH_EXISTS);

    let plan = guest.plan(&guest.root);
    let taken = guest.container().join(&plan.name);
    fs::create_dir_all(&taken).unwrap();
    fs::write(taken.join("mine"), "keep").unwrap();
    guest.assert_fails_clean(&plan, EC::FORK_WSL_TARGET_EXISTS);
    assert_eq!(fs::read_to_string(taken.join("mine")).unwrap(), "keep");
}

#[test]
fn git_refusal_reports_its_reason_and_removes_the_new_container() {
    let guest = Guest::new();
    // 已有名为 `fork` 的分支时，git 建不出 `fork/chat-*`。
    guest.git(&["branch", "fork"]);
    let error = guest.assert_fails_clean(&guest.plan(&guest.root), EC::FORK_WSL_FAILED);
    assert!(error.params().unwrap()["detail"].contains("refs/heads/fork"));
}

#[test]
fn failure_after_checkout_undoes_worktree_and_branch_only() {
    let guest = Guest::new();
    // 目录已不在的旧登记：从 guest 看，Windows git 建的 worktree 就是这样，不能被顺手 prune 掉。
    let foreign = guest.home.join("foreign");
    guest.git(&["worktree", "add", "-q", foreign.to_str().unwrap()]);
    fs::remove_dir_all(&foreign).unwrap();

    fs::write(guest.root.join("sub dir/file.txt"), "edited\n").unwrap();
    guest.hook("printf 'other\\n' > 'sub dir/file.txt'");
    let error = guest.assert_fails_clean(&guest.plan(&guest.root), EC::FORK_WSL_FAILED);
    assert!(error.params().unwrap()["detail"].contains("file.txt"));
    assert!(guest.state().1.contains("foreign"));
}

#[test]
fn running_past_the_deadline_rolls_back() {
    let guest = Guest::new();
    // 没有 `timeout` 命令的系统（macOS）要等下一步才发现超时，所以留一个待复制的文件。
    fs::write(guest.root.join("new.txt"), "new\n").unwrap();
    guest.hook("sleep 3");
    let plan = ForkPlan {
        deadline: Duration::from_secs(2),
        ..guest.plan(&guest.root)
    };
    guest.assert_fails_clean(&plan, EC::FORK_WSL_TIMEOUT);
}

#[test]
fn termination_during_checkout_rolls_back() {
    let guest = Guest::new();
    fs::write(guest.home.join(".bash_profile"), "export CCP_TEST_PID=$$\n").unwrap();
    guest.hook("kill -TERM \"$CCP_TEST_PID\"");
    let error = guest.assert_fails_clean(&guest.plan(&guest.root), EC::FORK_WSL_FAILED);
    assert!(error.params().unwrap()["detail"].contains("Interrupted"));
}

#[test]
fn result_that_cannot_reach_the_host_rolls_back() {
    let guest = Guest::new();
    let before = guest.state();
    let output = guest.run_with(&guest.plan(&guest.root), &["-c", "exec bash -l -s >&-"]);
    assert!(!output.status.success());
    assert_eq!(guest.state(), before);
}
