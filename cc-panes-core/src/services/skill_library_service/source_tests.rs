use super::*;

fn github(src: &str) -> (String, Option<String>, Option<String>) {
    match parse_probe_source(src, None).unwrap() {
        ProbeSource::Github {
            repo,
            git_ref,
            path,
        } => (repo.slug(), git_ref, path),
        other => panic!("{src} parsed as {other:?}"),
    }
}

fn git(src: &str) -> (String, Option<String>, Option<String>) {
    match parse_probe_source(src, None).unwrap() {
        ProbeSource::Git { url, git_ref, path } => (url, git_ref, path),
        other => panic!("{src} parsed as {other:?}"),
    }
}

#[test]
fn installer_commands_only_keep_the_source() {
    for command in [
        "npx skills add anthropics/skills",
        "npx -y skills@latest add anthropics/skills --skill pdf",
        "bunx skills add anthropics/skills",
        "pnpm dlx skills add -g anthropics/skills",
    ] {
        assert_eq!(github(command).0, "anthropics/skills", "{command}");
    }
    assert!(parse_probe_source("npx create-react-app x", None).is_err());
    assert!(parse_probe_source("npx skills remove x/y", None).is_err());
    assert!(parse_probe_source("npx skills add --all", None).is_err());
}

#[test]
fn github_forms() {
    assert_eq!(
        github("anthropics/skills"),
        ("anthropics/skills".into(), None, None)
    );
    assert_eq!(github("github.com/o/r").0, "o/r");
    assert_eq!(github("https://github.com/o/r.git").0, "o/r");
    assert_eq!(
        github("https://github.com/o/r/tree/main/skills/pdf"),
        ("o/r".into(), Some("main".into()), Some("skills/pdf".into()))
    );
    assert_eq!(
        github("https://github.com/o/r/blob/v1/skills/pdf/SKILL.md"),
        ("o/r".into(), Some("v1".into()), Some("skills/pdf".into()))
    );
    assert_eq!(
        github("https://github.com/o/r/tree/main"),
        ("o/r".into(), Some("main".into()), None)
    );
    assert!(parse_probe_source("https://github.com/o/r/issues/1", None).is_err());
}

#[test]
fn other_git_forms() {
    assert_eq!(
        git("https://gitlab.com/group/proj/-/tree/dev/skills/x"),
        (
            "https://gitlab.com/group/proj".into(),
            Some("dev".into()),
            Some("skills/x".into())
        )
    );
    assert_eq!(
        git("https://gitea.example.com/o/r/src/branch/main/sk"),
        (
            "https://gitea.example.com/o/r".into(),
            Some("main".into()),
            Some("sk".into())
        )
    );
    assert_eq!(
        git("https://git.example.com/o/r.git").0,
        "https://git.example.com/o/r.git"
    );
    assert_eq!(
        git("ssh://git@host:2222/o/r.git").0,
        "ssh://git@host:2222/o/r.git"
    );
    assert_eq!(
        git("git@gitlab.com:group/proj.git").0,
        "git@gitlab.com:group/proj.git"
    );
    assert_eq!(
        git("file:///srv/repos/skills").0,
        "file:///srv/repos/skills"
    );
}

#[test]
fn folder_forms() {
    let home = Path::new("/home/me");
    assert_eq!(
        parse_probe_source("~/skills/mine", Some(home)).unwrap(),
        ProbeSource::Folder {
            path: home.join("skills/mine")
        }
    );
    #[cfg(unix)]
    assert_eq!(
        parse_probe_source("/opt/skills", None).unwrap().kind(),
        SkillSourceKind::Folder
    );
    assert_eq!(
        parse_probe_source("C:\\skills\\x", None).unwrap().kind(),
        SkillSourceKind::Folder
    );
}

#[test]
fn rejects_dangerous_or_unknown_sources() {
    for src in [
        "",
        "   ",
        "-oProxyCommand=evil",
        "--upload-pack=touch /tmp/x",
        "ext::sh -c touch% /tmp/pwned",
        "ext::sh",
        "https://user:secret@github.com/o/r",
        "https://token@gitlab.com/g/p.git",
        "ssh://git:pw@host/o/r",
        "file://user@host/srv/x",
        "ftp://host/x",
        "https://github.com/o/r/tree/-evil/x",
        "https://github.com/o/r/tree/main/../../etc",
        "skills",
        "a/b/c",
        "npx skills add -- --upload-pack=x",
    ] {
        assert!(
            parse_probe_source(src, None).is_err(),
            "{src:?} must be rejected"
        );
    }
}
