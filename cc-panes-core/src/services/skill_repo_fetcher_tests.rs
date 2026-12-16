use super::*;

fn listing(paths: &[&str]) -> RepoListing {
    RepoListing {
        git_ref: "abc".to_string(),
        via_mirror: false,
        files: paths
            .iter()
            .map(|path| RepoFile {
                path: path.to_string(),
                size: Some(1),
            })
            .collect(),
        truncated: false,
    }
}

#[test]
fn rate_limit_headers_map_to_reset_time() {
    use reqwest::header::{HeaderMap, HeaderValue};
    let now = chrono::DateTime::<chrono::Utc>::from_timestamp(1_000, 0).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
    headers.insert("x-ratelimit-reset", HeaderValue::from_static("1700000000"));
    let limited = github_rate_limit_from_headers(403, &headers, now).unwrap();
    assert_eq!(
        limited.rate_limited_until(),
        Some("2023-11-14T22:13:20+00:00")
    );

    // 403 without rate-limit headers is a permission problem, not throttling.
    assert!(github_rate_limit_from_headers(403, &HeaderMap::new(), now).is_none());

    let mut retry = HeaderMap::new();
    retry.insert("retry-after", HeaderValue::from_static("60"));
    let limited = github_rate_limit_from_headers(429, &retry, now).unwrap();
    assert_eq!(
        limited.rate_limited_until(),
        Some("1970-01-01T00:17:40+00:00")
    );
    let bare = github_rate_limit_from_headers(429, &HeaderMap::new(), now).unwrap();
    assert!(bare.rate_limited_until().is_none());
    assert!(github_rate_limit_from_headers(500, &headers, now).is_none());
}

#[test]
fn parses_repo_specs() {
    for spec in [
        "anthropics/skills",
        "https://github.com/anthropics/skills",
        "https://github.com/anthropics/skills.git",
        "github.com/anthropics/skills/",
    ] {
        let parsed = SkillRepoFetcher::parse_repo(spec).unwrap();
        assert_eq!(parsed.owner, "anthropics");
        assert_eq!(parsed.repo, "skills");
    }
    assert!(SkillRepoFetcher::parse_repo("skills").is_err());
    assert!(SkillRepoFetcher::parse_repo("../x/y").is_err());
    assert!(SkillRepoFetcher::parse_repo("a b/c").is_err());
}

#[test]
fn rejects_unsafe_paths() {
    assert!(SkillRepoFetcher::is_safe_relative_path(
        "skills/pdf/SKILL.md"
    ));
    assert!(!SkillRepoFetcher::is_safe_relative_path("../SKILL.md"));
    assert!(!SkillRepoFetcher::is_safe_relative_path("skills/../../etc"));
    assert!(!SkillRepoFetcher::is_safe_relative_path("/abs/SKILL.md"));
    assert!(!SkillRepoFetcher::is_safe_relative_path("a\\b"));
    assert!(!SkillRepoFetcher::is_safe_relative_path("C:/x"));
}

#[test]
fn locates_skill_dir_by_hint_then_by_leaf_name_then_root() {
    let repo = listing(&[
        "README.md",
        "skills/pdf/SKILL.md",
        "skills/pdf/scripts/extract.py",
        "examples/deep/pdf/SKILL.md",
        "other/xlsx/SKILL.md",
    ]);
    assert_eq!(
        repo.locate_skill_dir(Some("skills/pdf"), "ignored"),
        Some("skills/pdf".to_string())
    );
    assert_eq!(
        repo.locate_skill_dir(Some("missing/dir"), "PDF"),
        Some("skills/pdf".to_string())
    );
    assert_eq!(
        repo.locate_skill_dir(None, "xlsx"),
        Some("other/xlsx".to_string())
    );
    assert_eq!(repo.locate_skill_dir(None, "nope"), None);

    let single = listing(&["SKILL.md", "scripts/run.sh"]);
    assert_eq!(
        single.locate_skill_dir(None, "anything"),
        Some(String::new())
    );
}

#[test]
fn files_under_only_returns_descendants() {
    let repo = listing(&[
        "skills/pdf/SKILL.md",
        "skills/pdf/scripts/a.py",
        "skills/pdfx/SKILL.md",
    ]);
    let files: Vec<&str> = repo
        .files_under("skills/pdf")
        .into_iter()
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(
        files,
        vec!["skills/pdf/SKILL.md", "skills/pdf/scripts/a.py"]
    );
}

#[test]
fn encodes_url_path_segments() {
    assert_eq!(encode_path("a b/c#d"), "a%20b/c%23d");
    assert_eq!(encode_path("skills/pdf/SKILL.md"), "skills/pdf/SKILL.md");
}
