use super::*;

#[test]
fn nested_repositories_block_scan_and_removal() {
    let sandbox = Sandbox::new();
    sandbox.write("app/composer.json", "{}");
    sandbox.write("app/vendor/pkg/src", "local");
    let service = DiskCleanupService::new();
    let vendor = sandbox.path("app/vendor");
    assert_eq!(
        paths(&sandbox.scan(&service, "app")),
        std::slice::from_ref(&vendor)
    );
    sandbox.write("app/vendor/pkg/.git", "gitdir: elsewhere");
    assert_eq!(service.clean(&vendor), DiskCleanOutcome::NotCleanable);
    assert!(paths(&sandbox.scan(&service, "app")).is_empty());
    fs::remove_file(sandbox.path("app/vendor/pkg/.git")).unwrap();
    sandbox.git("app/vendor/pkg", &["init", "-q"]);
    assert!(paths(&sandbox.scan(&service, "app")).is_empty());
}

#[test]
fn newly_registered_project_blocks_removal() {
    let sandbox = Sandbox::new();
    sandbox.write("app/package.json", "{}");
    sandbox.write("app/node_modules/pkg/src", "local");
    let service = DiskCleanupService::new();
    assert_eq!(paths(&sandbox.scan(&service, "app")).len(), 1);
    let path = sandbox.path("app/node_modules");
    let projects = [sandbox.path("app/node_modules/pkg")];
    assert_eq!(
        service.clean_protected(&path, &projects),
        DiskCleanOutcome::NotCleanable
    );
    let root = DiskScanRoot {
        path: sandbox.path("app"),
        registered: true,
    };
    assert!(paths(&service.scan_protected(&[root], &HashMap::new(), &projects)).is_empty());
}

#[test]
fn unc_roots_are_excluded_before_worktree_discovery() {
    assert!(!scan::is_local_path(r"\\wsl.localhost\Ubuntu\home\repo"));
    assert!(!scan::is_local_path(r"\\server\share\repo"));
    assert!(scan::is_local_path(r"C:\code\repo"));
}

#[test]
fn swift_build_checkouts_are_cleanable_unless_registered() {
    let sandbox = Sandbox::new();
    sandbox.write("app/Package.swift", "");
    sandbox.write("app/.build/checkouts/x/.git/HEAD", "ref: refs/heads/main");
    let service = DiskCleanupService::new();
    let build = sandbox.path("app/.build");
    let registered = [sandbox.path("app/.build/checkouts/x")];
    let root = DiskScanRoot {
        path: sandbox.path("app"),
        registered: true,
    };
    assert!(paths(&service.scan_protected(&[root], &HashMap::new(), &registered)).is_empty());
    assert_eq!(
        paths(&sandbox.scan(&service, "app")),
        std::slice::from_ref(&build)
    );
    assert_eq!(
        service.clean_protected(&build, &registered),
        DiskCleanOutcome::NotCleanable
    );
    assert!(matches!(
        service.clean(&build),
        DiskCleanOutcome::Cleaned { .. }
    ));
    assert!(!Path::new(&build).exists());
}
