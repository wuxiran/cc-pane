use super::*;
use std::fs;

fn setup() -> (SkillService, PathBuf) {
    let temp = std::env::temp_dir().join(format!("cc-panes-skill-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&temp).unwrap();
    (SkillService::new(), temp)
}

fn cleanup(path: &Path) {
    let _ = fs::remove_dir_all(path);
}

#[test]
fn test_list_empty() {
    let (svc, tmp) = setup();
    let path = tmp.to_str().unwrap();
    let result = svc.list_skills(path).unwrap();
    assert!(result.is_empty());
    cleanup(&tmp);
}

#[test]
fn test_save_and_get() {
    let (svc, tmp) = setup();
    let path = tmp.to_str().unwrap();

    let saved = svc
        .save_skill(
            path,
            "create-component",
            "# 创建组件\n\n请帮我创建一个 React 组件...",
        )
        .unwrap();
    assert_eq!(saved.name, "create-component");
    assert!(saved.content.contains("创建组件"));

    let found = svc.get_skill(path, "create-component").unwrap();
    assert!(found.is_some());
    assert_eq!(
        found.unwrap().content,
        "# 创建组件\n\n请帮我创建一个 React 组件..."
    );
    cleanup(&tmp);
}

#[test]
fn test_list_skills() {
    let (svc, tmp) = setup();
    let path = tmp.to_str().unwrap();

    svc.save_skill(path, "skill-b", "B content").unwrap();
    svc.save_skill(path, "skill-a", "A content").unwrap();

    let list = svc.list_skills(path).unwrap();
    assert_eq!(list.len(), 2);
    // 应该按名称排序
    assert_eq!(list[0].name, "skill-a");
    assert_eq!(list[1].name, "skill-b");
    cleanup(&tmp);
}

#[test]
fn test_delete() {
    let (svc, tmp) = setup();
    let path = tmp.to_str().unwrap();

    svc.save_skill(path, "to-delete", "content").unwrap();
    assert!(svc.delete_skill(path, "to-delete").unwrap());
    assert!(!svc.delete_skill(path, "to-delete").unwrap());
    assert!(svc.get_skill(path, "to-delete").unwrap().is_none());
    cleanup(&tmp);
}

#[test]
fn test_copy_skill() {
    let (svc, tmp) = setup();
    let src = tmp.join("project-a");
    let dst = tmp.join("project-b");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();

    svc.save_skill(
        src.to_str().unwrap(),
        "shared-skill",
        "# Shared\n\nContent here",
    )
    .unwrap();
    let copied = svc
        .copy_skill(src.to_str().unwrap(), dst.to_str().unwrap(), "shared-skill")
        .unwrap();

    assert_eq!(copied.name, "shared-skill");
    assert!(copied.content.contains("Shared"));

    let found = svc
        .get_skill(dst.to_str().unwrap(), "shared-skill")
        .unwrap();
    assert!(found.is_some());
    cleanup(&tmp);
}

#[test]
fn test_invalid_name() {
    let (svc, tmp) = setup();
    let path = tmp.to_str().unwrap();

    assert!(svc.save_skill(path, "", "content").is_err());
    assert!(svc.save_skill(path, "../escape", "content").is_err());
    assert!(svc.save_skill(path, "path/traversal", "content").is_err());
    assert!(svc.save_skill(path, "back\\slash", "content").is_err());
    assert!(svc.save_skill(path, ".hidden", "content").is_err());
    assert!(svc.save_skill(path, ".env", "content").is_err());
    cleanup(&tmp);
}

#[test]
fn test_update_existing() {
    let (svc, tmp) = setup();
    let path = tmp.to_str().unwrap();

    svc.save_skill(path, "my-skill", "version 1").unwrap();
    svc.save_skill(path, "my-skill", "version 2").unwrap();

    let found = svc.get_skill(path, "my-skill").unwrap().unwrap();
    assert_eq!(found.content, "version 2");
    cleanup(&tmp);
}
