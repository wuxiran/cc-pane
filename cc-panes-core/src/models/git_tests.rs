use super::*;

#[test]
fn repo_info_flattens_state_and_git_error_message() {
    let info = GitRepoInfo::failure(GitRepoState::GitError {
        message: "broken index".to_string(),
    });
    let value = serde_json::to_value(info).unwrap();
    assert_eq!(value["state"], "gitError");
    assert_eq!(value["message"], "broken index");
    assert!(value.get("repoRoot").is_some());
}
