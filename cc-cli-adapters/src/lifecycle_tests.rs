use super::*;
use crate::builtin_registry;
use std::fs;

/// 卸载范围快照：新增一项都要在这里写明，防止删除范围悄悄变大。
#[test]
fn declared_residues_are_exactly_the_known_set() {
    let codex_home = ResidueBase::WslCliHome {
        env: "CODEX_HOME",
        default_dir: ".codex",
    };
    let mut declared = Vec::new();
    for tool in builtin_registry().list_tools() {
        let adapter = builtin_registry().get(&tool.id).unwrap();
        for residue in adapter.uninstall_residues() {
            declared.push((tool.id.clone(), residue));
        }
    }
    declared.sort_by_key(|(id, residue)| (id.clone(), residue.path));
    let expected = [
        (
            "claude",
            UninstallResidue::host_backup(".claude.json.ccpanes.bak"),
        ),
        (
            "claude",
            UninstallResidue::wsl(
                ResidueBase::Home,
                ".claude/commands",
                ResidueKind::CommandsRoot,
            ),
        ),
        (
            "codex",
            UninstallResidue::host_recorded_backup(".codex/config.toml.bak"),
        ),
        (
            "codex",
            UninstallResidue::wsl(codex_home, "config.toml", ResidueKind::ManagedConfig),
        ),
        (
            "codex",
            UninstallResidue::wsl(codex_home, "skills", ResidueKind::SkillsRoot),
        ),
        (
            "grok",
            UninstallResidue::host_recorded_backup(".grok/config.toml.bak"),
        ),
    ];
    assert_eq!(
        declared,
        expected.map(|(id, residue)| (id.to_string(), residue))
    );
}

/// 只有 Claude 按「已登记目录」写信任；其余 CLI 收到请求也不落任何文件。
#[test]
fn only_claude_acts_on_registered_directory_trust() {
    let home = tempfile::tempdir().unwrap();
    let project = home.path().join("project");
    fs::create_dir_all(&project).unwrap();
    fs::write(home.path().join(".claude.json"), "{}").unwrap();
    let dirs = [project];
    for tool in builtin_registry().list_tools() {
        let adapter = builtin_registry().get(&tool.id).unwrap();
        assert_eq!(
            adapter.trusts_registered_directories(),
            tool.id == "claude",
            "{}",
            tool.id
        );
        if tool.id == "claude" {
            // 真实入口会读本进程的 CLAUDE_CONFIG_DIR，测试里不能调；见 claude_trust 的测试。
            continue;
        }
        adapter.prepare_trust(&TrustRequest::RegisteredLocal {
            home: home.path(),
            launch_dirs: &dirs,
            registered_dirs: &dirs,
            config_dirs: &[],
        });
    }
    assert_eq!(
        fs::read_to_string(home.path().join(".claude.json")).unwrap(),
        "{}"
    );
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 2);
}
