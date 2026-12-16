use super::*;

#[test]
fn test_title_to_filename() {
    assert_eq!(
        SpecService::title_to_filename("Add Dark Mode"),
        "add-dark-mode.spec.md"
    );
    assert_eq!(
        SpecService::title_to_filename("  Fix  Bug  "),
        "fix-bug.spec.md"
    );
    // 中文标题应保留中文字符
    assert_eq!(
        SpecService::title_to_filename("添加暗黑模式"),
        "添加暗黑模式.spec.md"
    );
    assert_eq!(
        SpecService::title_to_filename("Fix Bug 修复"),
        "fix-bug-修复.spec.md"
    );
}

#[test]
fn test_parse_tasks_section() {
    let content = r#"# Spec: Test
## Tasks (auto-synced from CC-Panes)
<!-- comment -->
- [x] Task 1
- [ ] Task 2
- [X] Task 3

## Log
"#;
    let tasks = SpecService::parse_tasks_section(content);
    assert_eq!(tasks.len(), 3);
    assert!(tasks[0].0);
    assert_eq!(tasks[0].1, "Task 1");
    assert!(!tasks[1].0);
    assert_eq!(tasks[1].1, "Task 2");
    assert!(tasks[2].0);
}

#[test]
fn test_parse_tasks_with_code_fence() {
    let content = r#"## Tasks
```
- [x] This should be ignored
```
- [ ] Real task
"#;
    let tasks = SpecService::parse_tasks_section(content);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].1, "Real task");
}

#[test]
fn test_replace_tasks_section() {
    let content = r#"# Spec
## Tasks (auto-synced from CC-Panes)
<!-- old -->
- [ ] old task

## Log
### 2026-03-15
"#;
    let new_tasks = "- [x] new task 1\n- [ ] new task 2";
    let result = SpecService::replace_tasks_section(content, new_tasks);
    assert!(result.contains("new task 1"));
    assert!(result.contains("new task 2"));
    assert!(result.contains("## Log"));
    assert!(!result.contains("old task"));
}

#[test]
fn test_append_to_log_section() {
    let content = "# Spec\n## Log\n";
    let result = SpecService::append_to_log_section(content, "2026-03-15", "ADDED `src/foo.ts`");
    assert!(result.contains("### 2026-03-15"));
    assert!(result.contains("- ADDED `src/foo.ts`"));
}

#[test]
fn test_append_to_log_section_existing_date() {
    // 当天已有条目时，新条目应追加到末尾而非日期标题后
    let content = "# Spec\n## Log\n### 2026-03-15\n- old entry 1\n- old entry 2\n";
    let result = SpecService::append_to_log_section(content, "2026-03-15", "NEW entry");
    let lines: Vec<&str> = result.lines().collect();
    // 找到所有条目的位置
    let old1_pos = lines
        .iter()
        .position(|l| l.contains("old entry 1"))
        .unwrap();
    let old2_pos = lines
        .iter()
        .position(|l| l.contains("old entry 2"))
        .unwrap();
    let new_pos = lines.iter().position(|l| l.contains("NEW entry")).unwrap();
    // 新条目应在所有旧条目之后
    assert!(new_pos > old1_pos, "NEW should be after old entry 1");
    assert!(new_pos > old2_pos, "NEW should be after old entry 2");
}

#[test]
fn test_strip_priority_suffix() {
    assert_eq!(
        SpecService::strip_priority_suffix("定义 CSS 变量 (高优先级)"),
        "定义 CSS 变量"
    );
    assert_eq!(
        SpecService::strip_priority_suffix("Some task (medium)"),
        "Some task"
    );
    assert_eq!(
        SpecService::strip_priority_suffix("Normal task"),
        "Normal task"
    );
}

#[test]
fn test_render_tasks_section() {
    let subtasks = vec![
        TodoSubtask {
            id: "1".to_string(),
            todo_id: "t1".to_string(),
            title: "Task A".to_string(),
            completed: true,
            sort_order: 0,
            created_at: "".to_string(),
        },
        TodoSubtask {
            id: "2".to_string(),
            todo_id: "t1".to_string(),
            title: "Task B".to_string(),
            completed: false,
            sort_order: 1,
            created_at: "".to_string(),
        },
    ];
    let md = SpecService::render_tasks_section(&subtasks);
    assert_eq!(md, "- [x] Task A\n- [ ] Task B");
}
